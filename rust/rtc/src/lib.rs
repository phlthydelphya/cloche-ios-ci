//! libwebrtc media with every encoded frame through the SFrame authority
//! ([`Media`]): the native shells' counterpart of the web's encoded transform
//! (`client/crypto-worker.js`).
//!
//! A protected sender seals each frame between the encoder and the
//! packetizer; a protected receiver opens each frame between the depacketizer
//! and the decoder. A frame that cannot be sealed or opened, or that is not
//! Opus audio or VP8 video, is dropped. There is no plaintext path: before an
//! epoch is installed, and after the transform is dropped, nothing is sent
//! and nothing is decoded.

use std::sync::{Arc, Mutex};

use cloche_primitives::Primitives;
use libwebrtc::native::frame_transformer::{FrameInfo, FrameKind, FrameTransform};
use libwebrtc::{rtp_receiver::RtpReceiver, rtp_sender::RtpSender};
use rustwinui_engine::media::Media;
use rustwinui_engine::sframe::Shape;

pub use libwebrtc;

pub mod call;
pub mod selftest;
pub mod ssrcs;

pub use call::{
    audio_source, camera_size, device_audio_ready, fit_camera, is_share_sound, screen_source,
    video_source, Audio, AudioSink, Call, ShareSound, Video, VideoSink, VoiceEnergy,
    CAMERA_MAX_WIDTH, HEARD_RATE, OWN_VOICE,
};

/// One sender serial's authority, shared by its senders and receivers. The
/// lock serializes installs, seals and opens, as the web's single worker does.
pub type SharedMedia = Arc<Mutex<Media>>;

/// The clear prefix and codec for one frame, as the web's `expectedShape`:
/// Opus keeps its TOC byte, VP8 its key- or delta-frame header.
pub fn shape(info: FrameInfo, mime_type: &str) -> Option<Shape> {
    match info.kind {
        FrameKind::Audio if mime_type.eq_ignore_ascii_case("audio/opus") => Some(Shape::OPUS),
        FrameKind::Video if mime_type.eq_ignore_ascii_case("video/vp8") => {
            Some(if info.key_frame {
                Shape::VP8_KEY
            } else {
                Shape::VP8_DELTA
            })
        }
        _ => None,
    }
}

/// Seals every frame `sender` emits. Keep the returned transform for as long
/// as the sender should send: dropping it stops the sender's media.
pub fn protect_sender(
    sender: &RtpSender,
    media: SharedMedia,
    p: &'static dyn Primitives,
) -> FrameTransform {
    FrameTransform::for_rtp_sender(sender, move |info, mime, frame, out| {
        let Some(shape) = shape(info, mime) else {
            return false;
        };
        let Ok(mut media) = media.lock() else {
            return false;
        };
        match media.seal(p, shape, frame) {
            Ok(wire) => {
                *out = wire;
                true
            }
            Err(_) => false,
        }
    })
}

/// Opens every frame `receiver` gets whose SSRC `current` accepts; the rest
/// are dropped unopened ([`ssrcs`], finding 7). Refusals to open are counted
/// in the authority's [`Media::stats`]. Dropping the returned transform stops
/// the receiver's media.
pub fn protect_receiver(
    receiver: &RtpReceiver,
    media: SharedMedia,
    p: &'static dyn Primitives,
    current: impl Fn(u32) -> bool + Send + Sync + 'static,
) -> FrameTransform {
    FrameTransform::for_rtp_receiver(receiver, move |info, mime, wire, out| {
        if !current(info.ssrc) {
            return false;
        }
        let Some(shape) = shape(info, mime) else {
            return false;
        };
        let Ok(mut media) = media.lock() else {
            return false;
        };
        match media.open(p, shape, wire) {
            Ok(frame) => {
                out.extend_from_slice(&frame);
                true
            }
            Err(_) => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(kind: FrameKind, key_frame: bool) -> FrameInfo {
        FrameInfo {
            kind,
            key_frame,
            ssrc: 1,
            payload_type: 111,
        }
    }

    #[test]
    fn shapes_match_the_web() {
        assert_eq!(
            shape(info(FrameKind::Audio, false), "audio/opus"),
            Some(Shape::OPUS)
        );
        assert_eq!(
            shape(info(FrameKind::Video, true), "video/VP8"),
            Some(Shape::VP8_KEY)
        );
        assert_eq!(
            shape(info(FrameKind::Video, false), "video/VP8"),
            Some(Shape::VP8_DELTA)
        );
    }

    #[test]
    fn other_codecs_are_dropped() {
        assert_eq!(shape(info(FrameKind::Video, true), "video/H264"), None);
        assert_eq!(shape(info(FrameKind::Audio, false), "audio/PCMU"), None);
        assert_eq!(shape(info(FrameKind::Audio, false), "video/VP8"), None);
    }
}
