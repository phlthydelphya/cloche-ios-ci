// Cloche patch: a generic encoded-frame transform (insertable streams) whose
// per-frame work runs in Rust. Not part of upstream LiveKit.
//
// Licensed under the Apache License, Version 2.0.

use cxx::SharedPtr;
use webrtc_sys::frame_transformer as sys_ft;

pub use sys_ft::ffi::{FrameInfo, FrameKind};

use crate::{rtp_receiver::RtpReceiver, rtp_sender::RtpSender};

/// One transform attached to a sender (between encoder and packetizer) or a
/// receiver (between depacketizer and decoder). `f` writes the new frame to
/// its `out` argument and returns true, or returns false to drop the frame.
/// It runs on libwebrtc's media threads and must not panic.
///
/// Dropping the last clone detaches `f` without restoring a pass-through:
/// the sender or receiver drops every frame until it is given a new transform.
#[derive(Clone)]
pub struct FrameTransform {
    _sys_handle: SharedPtr<sys_ft::ffi::FrameTransform>,
}

impl FrameTransform {
    pub fn for_rtp_sender<F>(sender: &RtpSender, f: F) -> Self
    where
        F: Fn(FrameInfo, &str, &[u8], &mut Vec<u8>) -> bool + Send + Sync + 'static,
    {
        let handler = Box::new(sys_ft::FrameTransformHandler(Box::new(f)));
        Self {
            _sys_handle: sys_ft::ffi::new_frame_transform_for_rtp_sender(
                sender.handle.sys_handle.clone(),
                handler,
            ),
        }
    }

    pub fn for_rtp_receiver<F>(receiver: &RtpReceiver, f: F) -> Self
    where
        F: Fn(FrameInfo, &str, &[u8], &mut Vec<u8>) -> bool + Send + Sync + 'static,
    {
        let handler = Box::new(sys_ft::FrameTransformHandler(Box::new(f)));
        Self {
            _sys_handle: sys_ft::ffi::new_frame_transform_for_rtp_receiver(
                receiver.handle.sys_handle.clone(),
                handler,
            ),
        }
    }
}
