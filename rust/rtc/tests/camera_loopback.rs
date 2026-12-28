//! The Windows camera's path, in one process: frames shaped as the Windows app sends them
//! (`core_media_send_nv12`: NV12 at the camera's own size and stride, timestamps from the
//! process's first frame), or as the Android app and the native host test send them (I420), go
//! from A's protected camera sender to B's protected receiver over loopback ICE, and B decodes
//! them. Each case runs twice: with the camera on from the call's start (the native host test),
//! and in the Windows app's order, where the call starts with the camera off and the app turns it
//! on and starts its frames a moment later (the `Media` event, then `SetCallCamera`).
//!
//! Prints frames decoded per second and the time to the first decoded frame, as a benchmark:
//!   cargo test -p cloche-rtc --test camera_loopback -- --nocapture --test-threads=1

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cloche_primitives::Primitives;
use cloche_rtc::{protect_receiver, protect_sender, SharedMedia};
use libwebrtc::{
    native::frame_transformer::FrameTransform,
    peer_connection::{AnswerOptions, OfferOptions, PeerConnection, PeerConnectionState},
    peer_connection_factory::{
        native::PeerConnectionFactoryExt, PeerConnectionFactory, RtcConfiguration,
    },
    prelude::MediaStreamTrack,
    video_frame::{
        BoxVideoBuffer, BoxVideoFrame, I420Buffer, NV12Buffer, VideoFrame, VideoRotation,
    },
    video_source::native::NativeVideoSource,
    video_stream::native::NativeVideoStream,
};
use rustwinui_engine::media::{Epoch, Media};
use tokio::sync::mpsc;
use tokio_stream::StreamExt;
use zeroize::Zeroizing;

fn p() -> &'static dyn Primitives {
    cloche_primitives::all_backends()[0]
}

#[derive(Clone, Copy, Debug)]
enum Feed {
    /// As `core_media_send_nv12`: NV12, the camera's planes copied row by row.
    Nv12 { stride_pad: u32 },
    /// As the native host test and the Android app: I420.
    I420,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Order {
    /// The camera is on before the call starts (the native host test).
    OnFromStart,
    /// The call starts with the camera off; it turns on and its frames start after (Windows).
    OnAfterStart,
}

#[derive(Debug)]
struct Result {
    decoded: u64,
    size: (u32, u32),
    first_ms: Option<u128>,
    opened: u64,
    dropped: u64,
}

const SECONDS: u64 = 3;
const FPS: u64 = 30;

fn epoch(epoch: u64, self_leaf: u32, roster: Vec<u32>) -> Epoch {
    Epoch {
        epoch,
        context_hash: [0xc0 + epoch as u8; 32],
        self_leaf,
        roster,
        base_key: Zeroizing::new(vec![0x50 + epoch as u8; 16]),
    }
}

/// A member's authority with `installed`, if any.
fn media(serial: u32, installed: Option<Epoch>) -> SharedMedia {
    let mut media = Media::new(serial);
    if let Some(e) = installed {
        media.install(p(), e, false).unwrap();
    }
    Arc::new(Mutex::new(media))
}

/// How the two members get their keys.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Keys {
    /// Both hold the same epoch before the first frame.
    Shared,
    /// As a guest is let in: the host sends alone in epoch 1 (roster: the host), the guest holds
    /// nothing; after a while the host commits epoch 2 with the guest and installs it, and the
    /// guest installs it a moment later, as the welcome reaches it.
    Admitted,
}

/// The core's `now_us`: microseconds since the first frame this process sent.
fn now_us() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    i64::try_from(START.get_or_init(Instant::now).elapsed().as_micros()).unwrap_or(i64::MAX)
}

/// One camera frame as the shell's camera gives it, with a bar that moves.
fn frame(feed: Feed, w: u32, h: u32, n: u64) -> BoxVideoFrame {
    let bar = (n * 8 % u64::from(w)) as usize;
    match feed {
        Feed::Nv12 { stride_pad } => {
            // The camera's planes, padded as Windows' SoftwareBitmap pads them.
            let (sy, suv) = ((w + stride_pad) as usize, (w + stride_pad) as usize);
            let (wu, hu) = (w as usize, h as usize);
            let mut y = vec![96u8; sy * hu];
            let uv = vec![128u8; suv * hu / 2];
            for row in y.chunks_mut(sy) {
                row[bar..(bar + 32).min(wu)].fill(235);
            }
            // core-ffi send_nv12 with no effect on.
            let mut buffer = NV12Buffer::new(w, h);
            let (dst_sy, dst_suv) = buffer.strides();
            let (dy, duv) = buffer.data_mut();
            for r in 0..hu {
                dy[r * dst_sy as usize..][..wu].copy_from_slice(&y[r * sy..][..wu]);
            }
            for r in 0..hu / 2 {
                duv[r * dst_suv as usize..][..wu].copy_from_slice(&uv[r * suv..][..wu]);
            }
            // Fitted to the web's camera size, as send_nv12 does.
            let buffer = cloche_rtc::fit_camera(buffer);
            let mut f = VideoFrame::new(
                VideoRotation::VideoRotation0,
                Box::new(buffer) as BoxVideoBuffer,
            );
            f.timestamp_us = now_us();
            f
        }
        Feed::I420 => {
            let mut buffer = I420Buffer::new(w, h);
            let (stride_y, _, _) = buffer.strides();
            let (y, u, v) = buffer.data_mut();
            y.fill(96);
            u.fill(128);
            v.fill(128);
            for row in y.chunks_mut(stride_y as usize) {
                row[bar..(bar + 32).min(w as usize)].fill(235);
            }
            let mut f = VideoFrame::new(
                VideoRotation::VideoRotation0,
                Box::new(buffer) as BoxVideoBuffer,
            );
            f.timestamp_us = now_us();
            f
        }
    }
}

async fn run(feed: Feed, w: u32, h: u32, order: Order, keys: Keys) -> Result {
    let (a_media, b_media) = match keys {
        Keys::Shared => (
            media(1, Some(epoch(1, 0, vec![0, 1]))),
            media(2, Some(epoch(1, 1, vec![0, 1]))),
        ),
        Keys::Admitted => (media(1, Some(epoch(1, 0, vec![0]))), media(2, None)),
    };
    let (a_keys, b_keys) = (a_media.clone(), b_media.clone());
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

    let decoded = Arc::new(AtomicU64::new(0));
    let size = Arc::new(Mutex::new((0u32, 0u32)));
    let seen = size.clone();
    let first = Arc::new(Mutex::new(None::<Instant>));
    let receiving: Arc<Mutex<Option<FrameTransform>>> = Arc::default();
    let (slot, bm, count, at) = (
        receiving.clone(),
        b_media.clone(),
        decoded.clone(),
        first.clone(),
    );
    let rt = tokio::runtime::Handle::current();
    b.on_track(Some(Box::new(move |event| {
        if let Ok(mut s) = slot.lock() {
            *s = Some(protect_receiver(&event.receiver, bm.clone(), p(), |_| true));
        }
        if let MediaStreamTrack::Video(track) = event.track {
            let (count, at, seen) = (count.clone(), at.clone(), seen.clone());
            rt.spawn(async move {
                let mut stream = NativeVideoStream::new(track);
                while let Some(f) = stream.next().await {
                    *seen.lock().unwrap() = (f.buffer.width(), f.buffer.height());
                    if count.fetch_add(1, Ordering::SeqCst) == 0 {
                        *at.lock().unwrap() = Some(Instant::now());
                    }
                }
            });
        }
    })));

    // The core's camera: cloche_rtc::video_source at 1280x720, frames at any size.
    let camera: NativeVideoSource =
        tokio::task::spawn_blocking(|| cloche_rtc::video_source(1280, 720))
            .await
            .unwrap()
            .unwrap();
    let track = factory.create_video_track("camera", camera.clone());
    track.set_enabled(order == Order::OnFromStart);
    let sender = a.add_track(track.clone().into(), &["call"]).unwrap();
    let _sending = protect_sender(&sender, a_media, p());

    let offer = a.create_offer(OfferOptions::default()).await.unwrap();
    a.set_local_description(offer.clone()).await.unwrap();
    b.set_remote_description(offer).await.unwrap();
    let answer = b.create_answer(AnswerOptions::default()).await.unwrap();
    b.set_local_description(answer.clone()).await.unwrap();
    a.set_remote_description(answer).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), connected.recv())
        .await
        .expect("B never connected");

    if order == Order::OnAfterStart {
        // The Media event reaches the app, which turns the camera on and starts its frames.
        tokio::time::sleep(Duration::from_millis(800)).await;
        track.set_enabled(true);
    }
    let mut started = Instant::now();
    let feeder = tokio::task::spawn_blocking(move || {
        let frames = if keys == Keys::Admitted {
            (SECONDS + 2) * FPS
        } else {
            SECONDS * FPS
        };
        for n in 0..frames {
            camera.capture_frame(&frame(feed, w, h, n));
            std::thread::sleep(Duration::from_millis(1000 / FPS));
        }
    });
    if keys == Keys::Admitted {
        // The host has been alone for 2 s; then the guest is let in.
        tokio::time::sleep(Duration::from_secs(2)).await;
        a_keys
            .lock()
            .unwrap()
            .install(p(), epoch(2, 0, vec![0, 1]), false)
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        b_keys
            .lock()
            .unwrap()
            .install(p(), epoch(2, 1, vec![0, 1]), false)
            .unwrap();
        started = Instant::now();
    }
    let _ = (&a_keys, &b_keys);
    feeder.await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    let (opened, dropped) = {
        let media = b_media.lock().unwrap();
        let stats = media.stats();
        (stats.decoded, stats.dropped.values().sum::<u64>())
    };
    let first_ms = first
        .lock()
        .unwrap()
        .map(|t| t.duration_since(started).as_millis());
    let result = Result {
        decoded: decoded.load(Ordering::SeqCst),
        size: *size.lock().unwrap(),
        first_ms,
        opened,
        dropped,
    };
    a.close();
    b.close();
    result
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

async fn check(feed: Feed, w: u32, h: u32, order: Order, keys: Keys) {
    let r = run(feed, w, h, order, keys).await;
    let fps = r.decoded as f64 / SECONDS as f64;
    println!(
        "{feed:?} {w}x{h} {order:?} {keys:?}: {fps:.1} decoded/s at {}x{}, first after {} ms, B opened {} frames, refused {}",
        r.size.0,
        r.size.1,
        r.first_ms.map_or("never".to_owned(), |m| m.to_string()),
        r.opened,
        r.dropped
    );
    assert!(
        r.decoded > SECONDS * FPS / 3,
        "{feed:?} {w}x{h} {order:?} {keys:?}: B decoded only {r:?}"
    );
    if let Feed::Nv12 { .. } = feed {
        let want = cloche_rtc::camera_size(w, h);
        assert_eq!(
            r.size, want,
            "{feed:?} {w}x{h}: B decoded {:?}, the web's size is {want:?}",
            r.size
        );
    }
    if keys == Keys::Shared {
        assert_eq!(r.dropped, 0, "{feed:?} {w}x{h} {order:?}: {r:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn i420_720p_on_from_start() {
    check(Feed::I420, 1280, 720, Order::OnFromStart, Keys::Shared).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nv12_720p_on_from_start() {
    check(
        Feed::Nv12 { stride_pad: 0 },
        1280,
        720,
        Order::OnFromStart,
        Keys::Shared,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nv12_720p_turned_on_after_start() {
    check(
        Feed::Nv12 { stride_pad: 0 },
        1280,
        720,
        Order::OnAfterStart,
        Keys::Shared,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn i420_720p_turned_on_after_start() {
    check(Feed::I420, 1280, 720, Order::OnAfterStart, Keys::Shared).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nv12_1080p_padded_turned_on_after_start() {
    check(
        Feed::Nv12 { stride_pad: 64 },
        1920,
        1080,
        Order::OnAfterStart,
        Keys::Shared,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nv12_vga_turned_on_after_start() {
    check(
        Feed::Nv12 { stride_pad: 0 },
        640,
        480,
        Order::OnAfterStart,
        Keys::Shared,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn i420_720p_guest_let_in_later() {
    check(Feed::I420, 1280, 720, Order::OnFromStart, Keys::Admitted).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nv12_720p_windows_order_guest_let_in_later() {
    check(
        Feed::Nv12 { stride_pad: 0 },
        1280,
        720,
        Order::OnAfterStart,
        Keys::Admitted,
    )
    .await;
}
