// Cloche patch: a generic encoded-frame transform whose per-frame work runs
// in Rust. See include/livekit/frame_transformer.h. Not part of upstream LiveKit.
//
// Licensed under the Apache License, Version 2.0.

use crate::impl_thread_safety;

#[cxx::bridge(namespace = "livekit_ffi")]
pub mod ffi {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[repr(i32)]
    pub enum FrameKind {
        Audio,
        Video,
    }

    /// What libwebrtc says about one encoded frame.
    #[derive(Debug, Clone, Copy)]
    pub struct FrameInfo {
        pub kind: FrameKind,
        /// Video only: the frame is a key frame.
        pub key_frame: bool,
        pub ssrc: u32,
        pub payload_type: u8,
    }

    extern "C++" {
        include!("livekit/rtp_sender.h");
        include!("livekit/rtp_receiver.h");

        type RtpSender = crate::rtp_sender::ffi::RtpSender;
        type RtpReceiver = crate::rtp_receiver::ffi::RtpReceiver;
    }

    unsafe extern "C++" {
        include!("livekit/frame_transformer.h");

        type FrameTransform;

        fn new_frame_transform_for_rtp_sender(
            sender: SharedPtr<RtpSender>,
            handler: Box<FrameTransformHandler>,
        ) -> SharedPtr<FrameTransform>;

        fn new_frame_transform_for_rtp_receiver(
            receiver: SharedPtr<RtpReceiver>,
            handler: Box<FrameTransformHandler>,
        ) -> SharedPtr<FrameTransform>;
    }

    extern "Rust" {
        type FrameTransformHandler;

        fn transform_frame(
            handler: &FrameTransformHandler,
            info: FrameInfo,
            mime_type: &str,
            data: &[u8],
            out: &mut Vec<u8>,
        ) -> bool;
    }
}

/// The per-frame work: write the transformed frame to `out` and return true
/// to pass it on, or return false to drop it. Runs on libwebrtc's media
/// threads and must not panic (a panic across this boundary aborts).
pub type TransformFn = dyn Fn(ffi::FrameInfo, &str, &[u8], &mut Vec<u8>) -> bool + Send + Sync;

pub struct FrameTransformHandler(pub Box<TransformFn>);

fn transform_frame(
    handler: &FrameTransformHandler,
    info: ffi::FrameInfo,
    mime_type: &str,
    data: &[u8],
    out: &mut Vec<u8>,
) -> bool {
    (handler.0)(info, mime_type, data, out)
}

impl_thread_safety!(ffi::FrameTransform, Send + Sync);
