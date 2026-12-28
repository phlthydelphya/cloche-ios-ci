//! The call's video on iOS: the camera's frames in (NV12 planes from a
//! `CVPixelBuffer`), and each shown member's latest frame out as BGRA, which
//! Swift draws as a `CGImage`. Only members Swift shows are converted.
//!
//! A video is an `Arc<Video>` handed to Swift as an opaque pointer, as a door
//! is: every call takes its own reference, and `cloche_video_free` drops
//! Swift's.

use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_void};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloche_android::planes::{copy_to_i420, Chroma, Plane};
use cloche_rtc::libwebrtc::video_frame::{
    BoxVideoFrame, I420Buffer, VideoFormatType, VideoFrame, VideoRotation,
};
use cloche_rtc::libwebrtc::video_source::native::NativeVideoSource;
use cloche_rtc::Audio;
use cloche_session::{CallVideo, Door};

use crate::{give, guard, text, walk, RoomFn, StepFn};

/// The camera's frames are sent at this size (AVCaptureSession's vga640x480).
const CAMERA_WIDTH: u32 = 640;
const CAMERA_HEIGHT: u32 = 480;
/// A member whose frames stopped this long ago has no tile.
const TILE_GONE: Duration = Duration::from_secs(2);
/// The largest side a shown frame keeps: the tiles are small on a phone.
const SHOWN_MAX: u32 = 1280;

/// What a member's camera has shown: frames so far, the latest size and when.
struct Tile {
    frames: u64,
    size: (u32, u32),
    at: Instant,
}

/// A shown member's latest frame, as BGRA rows `width * 4` bytes apart.
struct Picture {
    bgra: Vec<u8>,
    width: u32,
    height: u32,
    rotation: i32,
    seq: u64,
}

/// One call's video: the camera's source and the room's tiles.
pub struct Video {
    camera: Option<NativeVideoSource>,
    tiles: Mutex<HashMap<String, Tile>>,
    shown: Mutex<HashSet<String>>,
    pictures: Mutex<HashMap<String, Picture>>,
}

impl Video {
    /// The call's half of this video: the camera to send, and the sink.
    fn call(self: &Arc<Self>) -> CallVideo {
        let video = self.clone();
        CallVideo {
            camera: self.camera.clone(),
            sink: Some(Box::new(move |member, frame| video.frame(member, frame))),
        }
    }

    fn frame(&self, member: &str, frame: BoxVideoFrame) {
        let (width, height) = (frame.buffer.width(), frame.buffer.height());
        if let Ok(mut tiles) = self.tiles.lock() {
            let tile = tiles.entry(member.to_owned()).or_insert(Tile {
                frames: 0,
                size: (width, height),
                at: Instant::now(),
            });
            tile.frames += 1;
            tile.size = (width, height);
            tile.at = Instant::now();
        }
        let shown = self.shown.lock().is_ok_and(|s| s.contains(member));
        if !shown || width == 0 || height == 0 {
            return;
        }
        // Scaled down by libyuv as it converts, never past SHOWN_MAX on a side.
        let k = (SHOWN_MAX as f64 / width.max(height) as f64).min(1.0);
        let (w, h) = (
            ((width as f64 * k) as u32).max(1),
            ((height as f64 * k) as u32).max(1),
        );
        let (Ok(wi), Ok(hi)) = (i32::try_from(w), i32::try_from(h)) else {
            return;
        };
        let stride = w * 4;
        let mut bgra = vec![0u8; (stride * h) as usize];
        // libyuv's ARGB is B, G, R, A in memory: Core Graphics' 32BGRA.
        frame
            .buffer
            .to_argb(VideoFormatType::ARGB, &mut bgra, stride, wi, hi);
        let rotation = frame.rotation as i32;
        if let Ok(mut pictures) = self.pictures.lock() {
            let seq = pictures.get(member).map_or(1, |p| p.seq + 1);
            pictures.insert(
                member.to_owned(),
                Picture {
                    bgra,
                    width: w,
                    height: h,
                    rotation,
                    seq,
                },
            );
        }
    }
}

/// A new reference to the video behind `handle`, or `None` for null.
///
/// # Safety
/// `handle` is null or came from `cloche_video_new` and has not been passed to
/// `cloche_video_free`.
unsafe fn video(handle: *const Video) -> Option<Arc<Video>> {
    if handle.is_null() {
        return None;
    }
    Arc::increment_strong_count(handle);
    Some(Arc::from_raw(handle))
}

/// A call's video, sending the camera's frames when `camera`. Null on failure.
#[no_mangle]
pub extern "C" fn cloche_video_new(camera: bool) -> *const Video {
    guard(std::ptr::null(), || {
        let camera = if camera {
            match cloche_rtc::video_source(CAMERA_WIDTH, CAMERA_HEIGHT) {
                Ok(source) => Some(source),
                Err(_) => return std::ptr::null(),
            }
        } else {
            None
        };
        Arc::into_raw(Arc::new(Video {
            camera,
            tiles: Mutex::default(),
            shown: Mutex::default(),
            pictures: Mutex::default(),
        }))
    })
}

/// # Safety
/// `handle` is null or a live video, passed here once.
#[no_mangle]
pub unsafe extern "C" fn cloche_video_free(handle: *const Video) {
    guard((), || {
        if !handle.is_null() {
            drop(Arc::from_raw(handle));
        }
    })
}

fn rotation(degrees: i32) -> VideoRotation {
    match degrees {
        90 => VideoRotation::VideoRotation90,
        180 => VideoRotation::VideoRotation180,
        270 => VideoRotation::VideoRotation270,
        _ => VideoRotation::VideoRotation0,
    }
}

/// One camera image to send: a bi-planar 4:2:0 image (NV12), `y_len` bytes of
/// luma rows `y_stride` apart, then `uv_len` bytes of interleaved Cb Cr rows
/// `uv_stride` apart. `degrees` is its clockwise rotation. Ignored when the
/// video sends no camera, or a plane is too short for its strides.
///
/// # Safety
/// `handle` is null or a live video; the planes stay valid (the pixel buffer
/// locked) until this returns.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn cloche_video_camera_frame(
    handle: *const Video,
    y: *const u8,
    y_len: usize,
    y_stride: usize,
    uv: *const u8,
    uv_len: usize,
    uv_stride: usize,
    width: u32,
    height: u32,
    degrees: i32,
    timestamp_us: i64,
) {
    guard((), || {
        let Some(video) = video(handle) else {
            return;
        };
        let Some(camera) = video.camera.as_ref() else {
            return;
        };
        if y.is_null() || uv.is_null() || uv_len < 2 {
            return;
        }
        let y = std::slice::from_raw_parts(y, y_len);
        let uv = std::slice::from_raw_parts(uv, uv_len);
        let chroma = Chroma {
            u: uv,
            v: &uv[1..],
            stride: uv_stride,
            pixel_stride: 2,
        };
        let mut buffer = I420Buffer::new(width, height);
        let (sy, su, sv) = buffer.strides();
        let (dy, du, dv) = buffer.data_mut();
        let dst = [
            Plane::new(dy, sy as usize),
            Plane::new(du, su as usize),
            Plane::new(dv, sv as usize),
        ];
        let copied = copy_to_i420(
            Plane::new(y, y_stride),
            chroma,
            width as usize,
            height as usize,
            dst,
        );
        if !copied {
            return;
        }
        let mut frame = VideoFrame::new(rotation(degrees), buffer);
        frame.timestamp_us = timestamp_us;
        camera.capture_frame(&frame);
    })
}

/// The members whose cameras are showing, one `"<id> <frames> <width> <height>"`
/// a line, sorted; free it.
///
/// # Safety
/// `handle` is null or a live video.
#[no_mangle]
pub unsafe extern "C" fn cloche_video_tiles(handle: *const Video) -> *mut c_char {
    let lines = guard(String::new(), || {
        let Some(video) = video(handle) else {
            return String::new();
        };
        let Ok(tiles) = video.tiles.lock() else {
            return String::new();
        };
        let mut lines: Vec<String> = tiles
            .iter()
            .filter(|(_, t)| t.at.elapsed() < TILE_GONE)
            .map(|(id, t)| format!("{id} {} {} {}", t.frames, t.size.0, t.size.1))
            .collect();
        lines.sort();
        lines.join("\n")
    });
    give(lines)
}

/// Keeps `member`'s latest frame from now on (`shown`), or stops and lets it go.
///
/// # Safety
/// `handle` is null or a live video; `member` is null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_video_show(
    handle: *const Video,
    member: *const c_char,
    shown: bool,
) {
    guard((), || {
        let (Some(video), Some(member)) = (video(handle), text(member)) else {
            return;
        };
        if let Ok(mut s) = video.shown.lock() {
            if shown {
                s.insert(member.to_owned());
            } else {
                s.remove(member);
            }
        }
        if !shown {
            if let Ok(mut p) = video.pictures.lock() {
                p.remove(member);
            }
        }
    })
}

/// `member`'s latest frame, if newer than `seen`: copies its BGRA rows
/// (`width * 4` bytes apart) into `out` when `cap` holds them, and says its
/// size, rotation in degrees and number. Returns the bytes the frame needs, or
/// 0 when there is none newer than `seen`.
///
/// # Safety
/// `handle` is null or a live video; `member` is null or NUL-terminated; `out`
/// is null or holds `cap` bytes; the other pointers are valid.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn cloche_video_frame(
    handle: *const Video,
    member: *const c_char,
    seen: u64,
    out: *mut u8,
    cap: usize,
    width: *mut u32,
    height: *mut u32,
    degrees: *mut i32,
    seq: *mut u64,
) -> usize {
    guard(0, || {
        let (Some(video), Some(member)) = (video(handle), text(member)) else {
            return 0;
        };
        let Ok(pictures) = video.pictures.lock() else {
            return 0;
        };
        let Some(p) = pictures.get(member) else {
            return 0;
        };
        if p.seq <= seen {
            return 0;
        }
        if !width.is_null() {
            *width = p.width;
        }
        if !height.is_null() {
            *height = p.height;
        }
        if !degrees.is_null() {
            *degrees = p.rotation;
        }
        if !out.is_null() && cap >= p.bgra.len() {
            std::ptr::copy_nonoverlapping(p.bgra.as_ptr(), out, p.bgra.len());
            if !seq.is_null() {
                *seq = p.seq;
            }
        }
        p.bgra.len()
    })
}

/// As `cloche_door_enter`, and once in the room joins the call with the
/// device's microphone and speaker, and with `video` (null for none): its
/// camera, and the room's cameras; `quiet` turns on the microphone's noise
/// suppression. Only with the microphone permission granted, and the audio
/// session set for a call.
///
/// # Safety
/// As `cloche_door_enter`; `video` is null or a live video.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn cloche_door_enter_call(
    handle: *const Door,
    link: *const c_char,
    name: *const c_char,
    context: *mut c_void,
    on_step: StepFn,
    on_room: RoomFn,
    video_handle: *const Video,
    quiet: bool,
) -> i32 {
    let video = guard(None, || video(video_handle)).map_or_else(CallVideo::default, |v| v.call());
    walk(
        handle,
        link,
        name,
        context,
        on_step,
        on_room,
        |d, l, n, s| d.enter_call(l, n, Audio::Device { quiet }, video, s),
    )
}

/// As `cloche_door_enter_call`, for a host: opens a new room on the server at
/// `origin` and hosts it in the call.
///
/// # Safety
/// As `cloche_door_enter_call`.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn cloche_door_host_call(
    handle: *const Door,
    origin: *const c_char,
    name: *const c_char,
    context: *mut c_void,
    on_step: StepFn,
    on_room: RoomFn,
    video_handle: *const Video,
    quiet: bool,
) -> i32 {
    let video = guard(None, || video(video_handle)).map_or_else(CallVideo::default, |v| v.call());
    walk(
        handle,
        origin,
        name,
        context,
        on_step,
        on_room,
        |d, o, n, s| d.host_call(o, n, Audio::Device { quiet }, video, s),
    )
}
