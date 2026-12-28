//! The test feeds the native examples send: a 440 Hz tone and a bar
//! sweeping across grey.

use std::time::{Duration, Instant};

use cloche_rtc::libwebrtc::audio_frame::AudioFrame;
use cloche_rtc::libwebrtc::audio_source::native::NativeAudioSource;
use cloche_rtc::libwebrtc::video_frame::{I420Buffer, VideoFrame, VideoRotation};
use cloche_rtc::libwebrtc::video_source::native::NativeVideoSource;

const RATE: u32 = 48_000;
const TEN_MS: u32 = RATE / 100;
const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;
pub const FPS: u64 = 15;

/// A 440 Hz tone, fed every 10 ms.
pub fn tone() -> NativeAudioSource {
    let audio = cloche_rtc::audio_source();
    let tone = audio.clone();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut phase = 0f32;
            let mut tick = tokio::time::interval(Duration::from_millis(10));
            loop {
                tick.tick().await;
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
                let _ = tone.capture_frame(&frame).await;
            }
        });
    });

    audio
}

/// A bar sweeping across grey: VP8 has motion to code, so every frame costs bits.
pub fn pattern() -> NativeVideoSource {
    let camera = cloche_rtc::video_source(WIDTH, HEIGHT).expect("video source");
    let feed = camera.clone();
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut n = 0u64;
        loop {
            n += 1;
            let mut buffer = I420Buffer::new(WIDTH, HEIGHT);
            let (stride_y, _, _) = buffer.strides();
            let (y, u, v) = buffer.data_mut();
            y.fill(96);
            u.fill(128);
            v.fill(128);
            let bar = (n * 8 % WIDTH as u64) as usize;
            for row in y.chunks_mut(stride_y as usize) {
                row[bar..(bar + 32).min(WIDTH as usize)].fill(235);
            }
            let mut frame = VideoFrame::new(VideoRotation::VideoRotation0, buffer);
            frame.timestamp_us = start.elapsed().as_micros() as i64;
            feed.capture_frame(&frame);
            std::thread::sleep(Duration::from_millis(1000 / FPS));
        }
    });
    camera
}
