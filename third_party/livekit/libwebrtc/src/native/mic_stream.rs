//! The device microphone's sound, as the call sends it. (Cloche)
//!
//! A device track's source hands no samples to its sinks: the audio module
//! gives them to the senders itself. So this listens where the factory's voice
//! processing ends, after echo cancelling, gain control and noise suppression.

use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use cxx::SharedPtr;
use tokio_stream::Stream;
use webrtc_sys::{audio_track as sys_at, peer_connection_factory as sys_pcf};

use super::audio_stream::{AudioFrameQueue, AudioTrackObserver};
use crate::{audio_frame::AudioFrame, peer_connection_factory::PeerConnectionFactory};

/// As many 10 ms frames as an audio track's stream holds by default.
const QUEUE_SIZE_FRAMES: usize = 10;

/// The microphone of one factory, while this lives. A factory has one: a new
/// one takes the sound from the last. It hears a muted track's microphone
/// too, so whoever listens stops when the member mutes.
pub struct MicStream {
    factory: SharedPtr<sys_pcf::ffi::PeerConnectionFactory>,
    frame_queue: Arc<AudioFrameQueue>,
}

impl MicStream {
    pub fn new(factory: &PeerConnectionFactory, sample_rate: i32, num_channels: i32) -> Self {
        let factory = factory.handle.sys_handle.clone();
        let frame_queue = Arc::new(AudioFrameQueue::new(Some(QUEUE_SIZE_FRAMES)));
        let observer = Arc::new(AudioTrackObserver { frame_queue: frame_queue.clone() });
        factory.set_mic_sink(sys_at::ffi::new_native_audio_sink(
            Box::new(sys_at::AudioSinkWrapper::new(observer)),
            sample_rate,
            num_channels,
        ));
        Self { factory, frame_queue }
    }
}

impl Drop for MicStream {
    fn drop(&mut self) {
        self.factory.set_mic_sink(SharedPtr::null());
        self.frame_queue.close();
    }
}

impl Stream for MicStream {
    type Item = AudioFrame<'static>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context) -> Poll<Option<Self::Item>> {
        self.frame_queue.poll_recv(cx)
    }
}
