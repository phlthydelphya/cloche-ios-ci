//! A two-member call inside one process: audio from A to B over loopback ICE,
//! with A's sender and B's receiver protected. The desktop tests and the
//! Android app's instrumented test run the same call, so both prove the
//! transform is in libwebrtc's media path and fails closed.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cloche_primitives::Primitives;
use libwebrtc::{
    audio_frame::AudioFrame,
    audio_source::{native::NativeAudioSource, AudioSourceOptions},
    native::frame_transformer::FrameTransform,
    peer_connection::{AnswerOptions, OfferOptions, PeerConnection, PeerConnectionState},
    peer_connection_factory::{
        native::PeerConnectionFactoryExt, PeerConnectionFactory, RtcConfiguration,
    },
};
use rustwinui_engine::media::{Epoch, Media};
use rustwinui_engine::sframe::Drop;
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::{protect_receiver, protect_sender, SharedMedia};

const RATE: u32 = 48_000;
const TEN_MS: u32 = RATE / 100;

/// What B's authority saw during the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Received {
    /// Frames B opened.
    pub opened: u64,
    /// Frames B refused because it had no epoch.
    pub not_enabled: u64,
    /// Frames B refused for any other reason.
    pub other: u64,
}

/// Runs a two-second call from A (leaf 0) to B (leaf 1). Each side has epoch 1
/// installed only if its flag is set.
pub async fn loopback(
    p: &'static dyn Primitives,
    sender_ready: bool,
    receiver_ready: bool,
) -> Result<Received, String> {
    let a_media = member(p, 1, 0, sender_ready)?;
    let b_media = member(p, 2, 1, receiver_ready)?;

    let factory = PeerConnectionFactory::default();
    let config = RtcConfiguration::default();
    let a = factory
        .create_peer_connection(config.clone())
        .map_err(|e| e.to_string())?;
    let b = factory
        .create_peer_connection(config)
        .map_err(|e| e.to_string())?;
    let result = call(p, &factory, &a, &b, a_media, b_media.clone()).await;
    a.close();
    b.close();
    result?;

    let media = b_media.lock().map_err(|_| "B's authority is poisoned")?;
    let stats = media.stats();
    let not_enabled = stats.dropped.get(&Drop::NotEnabled).copied().unwrap_or(0);
    Ok(Received {
        opened: stats.decoded,
        not_enabled,
        other: stats.dropped.values().sum::<u64>() - not_enabled,
    })
}

/// Epoch 1 for two members, as the MLS media descriptor gives it.
fn member(
    p: &'static dyn Primitives,
    serial: u32,
    self_leaf: u32,
    installed: bool,
) -> Result<SharedMedia, String> {
    let mut media = Media::new(serial);
    if installed {
        let epoch = Epoch {
            epoch: 1,
            context_hash: [0xc1; 32],
            self_leaf,
            roster: vec![0, 1],
            base_key: Zeroizing::new(vec![0x5a; 16]),
        };
        media.install(p, epoch, false)?;
    }
    Ok(Arc::new(Mutex::new(media)))
}

async fn call(
    p: &'static dyn Primitives,
    factory: &PeerConnectionFactory,
    a: &PeerConnection,
    b: &PeerConnection,
    a_media: SharedMedia,
    b_media: SharedMedia,
) -> Result<(), String> {
    trickle(a, b);
    trickle(b, a);
    let (up, mut connected) = mpsc::unbounded_channel();
    b.on_connection_state_change(Some(Box::new(move |state| {
        if state == PeerConnectionState::Connected {
            let _ = up.send(());
        }
    })));

    let receiving: Arc<Mutex<Option<FrameTransform>>> = Arc::default();
    let slot = receiving.clone();
    b.on_track(Some(Box::new(move |event| {
        if let Ok(mut slot) = slot.lock() {
            *slot = Some(protect_receiver(
                &event.receiver,
                b_media.clone(),
                p,
                |_| true,
            ));
        }
    })));

    let source = NativeAudioSource::new(AudioSourceOptions::default(), RATE, 1, 100);
    let track = factory.create_audio_track("mic", source.clone());
    let sender = a
        .add_track(track.into(), &["call"])
        .map_err(|e| e.to_string())?;
    let _sending = protect_sender(&sender, a_media, p);

    let offer = a
        .create_offer(OfferOptions::default())
        .await
        .map_err(|e| e.to_string())?;
    a.set_local_description(offer.clone())
        .await
        .map_err(|e| e.to_string())?;
    b.set_remote_description(offer)
        .await
        .map_err(|e| e.to_string())?;
    let answer = b
        .create_answer(AnswerOptions::default())
        .await
        .map_err(|e| e.to_string())?;
    b.set_local_description(answer.clone())
        .await
        .map_err(|e| e.to_string())?;
    a.set_remote_description(answer)
        .await
        .map_err(|e| e.to_string())?;

    tokio::time::timeout(Duration::from_secs(10), connected.recv())
        .await
        .map_err(|_| "B never connected")?
        .ok_or("B never connected")?;

    // A 440 Hz tone, so Opus has something to encode.
    let mut phase = 0f32;
    for _ in 0..200 {
        let samples: Vec<i16> = (0..TEN_MS)
            .map(|_| {
                phase += 440.0 * std::f32::consts::TAU / RATE as f32;
                (phase.sin() * 8_000.0) as i16
            })
            .collect();
        let frame = AudioFrame {
            data: samples.into(),
            sample_rate: RATE,
            num_channels: 1,
            samples_per_channel: TEN_MS,
        };
        source
            .capture_frame(&frame)
            .await
            .map_err(|e| e.to_string())?;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;

    if receiving.lock().map(|r| r.is_none()).unwrap_or(true) {
        return Err("B never saw A's track".into());
    }
    Ok(())
}

/// Hands every ICE candidate `from` gathers to `to`.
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
