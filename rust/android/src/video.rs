//! The call's video on Android: the camera's frames in, and each member's
//! frames drawn straight into a `Surface` the app hands over, on the call's
//! video thread. No frame crosses into the JVM.
//!
//! A video is an `Arc<Video>` passed to Kotlin as a `long`, as a door is:
//! every call takes its own reference, and `videoFree` drops Kotlin's.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloche_rtc::libwebrtc::native::yuv_helper;
use cloche_rtc::libwebrtc::video_frame::{
    BoxVideoFrame, I420Buffer, VideoFormatType, VideoFrame, VideoRotation,
};
use cloche_rtc::libwebrtc::video_source::native::NativeVideoSource;
use cloche_rtc::ShareSound;
use cloche_session::{CallVideo, Screen};
use jni::objects::{JByteBuffer, JClass, JObject, JObjectArray, JShortArray, JString};
use jni::sys::{jboolean, jint, jlong, jobjectArray, JNI_FALSE};
use jni::JNIEnv;

use crate::planes::{copy_to_i420, rgba_fits, Chroma, Plane};
use crate::{door, guard, jbool, string};

/// The camera's frames are asked for at this size (CameraX's default for analysis).
const CAMERA_WIDTH: u32 = 640;
const CAMERA_HEIGHT: u32 = 480;
/// A member whose frames stopped this long ago has no tile.
const TILE_GONE: Duration = Duration::from_secs(2);
/// `WINDOW_FORMAT_RGBA_8888` (android/native_window.h).
const RGBA_8888: i32 = 1;

#[repr(C)]
struct ANativeWindow {
    _private: [u8; 0],
}

/// `ANativeWindow_Buffer` (android/native_window.h).
#[repr(C)]
struct WindowBuffer {
    width: i32,
    height: i32,
    /// In pixels.
    stride: i32,
    format: i32,
    bits: *mut c_void,
    reserved: [u32; 6],
}

#[link(name = "android")]
extern "C" {
    fn ANativeWindow_fromSurface(
        env: *mut jni::sys::JNIEnv,
        surface: jni::sys::jobject,
    ) -> *mut ANativeWindow;
    fn ANativeWindow_release(window: *mut ANativeWindow);
    fn ANativeWindow_setBuffersGeometry(
        window: *mut ANativeWindow,
        width: i32,
        height: i32,
        format: i32,
    ) -> i32;
    fn ANativeWindow_lock(
        window: *mut ANativeWindow,
        buffer: *mut WindowBuffer,
        dirty: *mut c_void,
    ) -> i32;
    fn ANativeWindow_unlockAndPost(window: *mut ANativeWindow) -> i32;
}

/// One reference to a `Surface`'s native window, released on drop.
struct Window {
    raw: *mut ANativeWindow,
    /// The buffer size last set, so it is set again only when frames change size.
    size: (u32, u32),
}

// ANativeWindow is reference counted and safe to use from any thread; this
// one is only used under `Video::windows`' lock.
unsafe impl Send for Window {}

impl Window {
    /// Draws `frame` scaled to the surface by the compositor. A refused buffer
    /// skips the frame and sets the geometry again with the next one.
    fn draw(&mut self, frame: &BoxVideoFrame) {
        let (width, height) = (frame.buffer.width(), frame.buffer.height());
        let (Ok(w), Ok(h)) = (i32::try_from(width), i32::try_from(height)) else {
            return;
        };
        unsafe {
            if self.size != (width, height) {
                if ANativeWindow_setBuffersGeometry(self.raw, w, h, RGBA_8888) != 0 {
                    return;
                }
                self.size = (width, height);
            }
            let mut buffer: WindowBuffer = std::mem::zeroed();
            if ANativeWindow_lock(self.raw, &mut buffer, std::ptr::null_mut()) != 0 {
                // Set the geometry again with the next frame.
                self.size = (0, 0);
                return;
            }
            let fits = buffer.format == RGBA_8888
                && buffer.width == w
                && buffer.height == h
                && buffer.stride >= w
                && !buffer.bits.is_null();
            if fits {
                let stride = buffer.stride as usize * 4;
                let pixels = std::slice::from_raw_parts_mut(
                    buffer.bits.cast::<u8>(),
                    stride * height as usize,
                );
                // libyuv's ABGR is R, G, B, A in memory: RGBA_8888.
                frame
                    .buffer
                    .to_argb(VideoFormatType::ABGR, pixels, stride as u32, w, h);
            }
            ANativeWindow_unlockAndPost(self.raw);
            if !fits {
                self.size = (0, 0);
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe { ANativeWindow_release(self.raw) }
    }
}

/// What a member's camera has shown: frames so far, the latest size and when.
struct Tile {
    frames: u64,
    size: (u32, u32),
    at: Instant,
}

/// One call's video: the camera's source, this member's screen (and its
/// sound) while it shares, and the room's tiles.
pub struct Video {
    camera: Option<NativeVideoSource>,
    screen: Mutex<Option<NativeVideoSource>>,
    sound: Mutex<Option<ShareSound>>,
    tiles: Mutex<HashMap<String, Tile>>,
    windows: Mutex<HashMap<String, Window>>,
}

impl Video {
    /// The call's half of this video: the camera to send, and the sink.
    pub fn call(self: &Arc<Self>) -> CallVideo {
        let video = self.clone();
        CallVideo {
            camera: self.camera.clone(),
            sink: Some(Box::new(move |member, frame| video.frame(member, frame))),
        }
    }

    fn frame(&self, member: &str, frame: BoxVideoFrame) {
        let size = (frame.buffer.width(), frame.buffer.height());
        if let Ok(mut tiles) = self.tiles.lock() {
            let tile = tiles.entry(member.to_owned()).or_insert(Tile {
                frames: 0,
                size,
                at: Instant::now(),
            });
            tile.frames += 1;
            tile.size = size;
            tile.at = Instant::now();
        }
        // A refused buffer (the surface resizing or going away) skips this frame
        // only: the shell owns the window's life, and hides it before its
        // surface goes. Dropping it here left the tile black after a relaunch.
        if let Ok(mut windows) = self.windows.lock() {
            if let Some(window) = windows.get_mut(member) {
                window.draw(&frame);
            }
        }
    }
}

/// The camera's frame as I420. None if a plane is too short for its strides.
fn i420(y: Plane<&[u8]>, chroma: Chroma, width: u32, height: u32) -> Option<I420Buffer> {
    let mut buffer = I420Buffer::new(width, height);
    let (sy, su, sv) = buffer.strides();
    let (dy, du, dv) = buffer.data_mut();
    let dst = [
        Plane::new(dy, sy as usize),
        Plane::new(du, su as usize),
        Plane::new(dv, sv as usize),
    ];
    copy_to_i420(y, chroma, width as usize, height as usize, dst).then_some(buffer)
}

fn rotation(degrees: jint) -> VideoRotation {
    match degrees {
        90 => VideoRotation::VideoRotation90,
        180 => VideoRotation::VideoRotation180,
        270 => VideoRotation::VideoRotation270,
        _ => VideoRotation::VideoRotation0,
    }
}

/// A new reference to the video behind `handle`, or `None` for 0.
///
/// # Safety
/// `handle` is 0 or came from `videoNew` and has not been passed to `videoFree`.
pub unsafe fn video(handle: jlong) -> Option<Arc<Video>> {
    let ptr = handle as *const Video;
    if ptr.is_null() {
        return None;
    }
    Arc::increment_strong_count(ptr);
    Some(Arc::from_raw(ptr))
}

/// A call's video, sending the camera's frames when `camera`. 0 on failure.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_videoNew(
    _env: JNIEnv,
    _class: JClass,
    camera: jboolean,
) -> jlong {
    guard(0, || {
        let camera = if camera != JNI_FALSE {
            match cloche_rtc::video_source(CAMERA_WIDTH, CAMERA_HEIGHT) {
                Ok(source) => Some(source),
                Err(_) => return 0,
            }
        } else {
            None
        };
        let video = Video {
            camera,
            screen: Mutex::default(),
            sound: Mutex::default(),
            tiles: Mutex::default(),
            windows: Mutex::default(),
        };
        Arc::into_raw(Arc::new(video)) as jlong
    })
}

/// One camera image (YUV_420_888 planes, as direct buffers) to send.
/// `rotation` is the image's clockwise rotation in degrees. Ignored when the
/// video sends no camera, or a plane is too short for its strides.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `videoNew`; the buffers stay valid
/// (the image open) until this returns.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_videoCameraFrame(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    y: JByteBuffer,
    y_stride: jint,
    u: JByteBuffer,
    v: JByteBuffer,
    uv_stride: jint,
    uv_pixel_stride: jint,
    width: jint,
    height: jint,
    degrees: jint,
    timestamp_us: jlong,
) {
    guard((), || {
        let Some(video) = (unsafe { video(handle) }) else {
            return;
        };
        let Some(camera) = video.camera.as_ref() else {
            return;
        };
        let plane = |b: &JByteBuffer| -> Option<&[u8]> {
            let ptr = env.get_direct_buffer_address(b).ok()?;
            let len = env.get_direct_buffer_capacity(b).ok()?;
            (!ptr.is_null()).then(|| unsafe { std::slice::from_raw_parts(ptr, len) })
        };
        let (Some(y), Some(u), Some(v)) = (plane(&y), plane(&u), plane(&v)) else {
            return;
        };
        let [Ok(y_stride), Ok(uv_stride), Ok(uv_pixel_stride), Ok(width), Ok(height)] =
            [y_stride, uv_stride, uv_pixel_stride, width, height].map(u32::try_from)
        else {
            return;
        };
        let chroma = Chroma {
            u,
            v,
            stride: uv_stride as usize,
            pixel_stride: uv_pixel_stride as usize,
        };
        let Some(buffer) = i420(Plane::new(y, y_stride as usize), chroma, width, height) else {
            return;
        };
        let mut frame = VideoFrame::new(rotation(degrees), buffer);
        frame.timestamp_us = timestamp_us;
        camera.capture_frame(&frame);
    })
}

/// Shares this member's screen, `width` x `height`, with the room: frames
/// then come through `videoScreenFrame`, and with `sound`, the share's sound
/// through `videoScreenSound`. The outcome arrives as a `myshare` room
/// event. False outside a room's call or for a bad size.
///
/// # Safety (Kotlin's side)
/// `door` and `video` are 0 or live handles from `doorNew` and `videoNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorShareStart(
    _env: JNIEnv,
    _class: JClass,
    door_handle: jlong,
    video_handle: jlong,
    width: jint,
    height: jint,
    sound: jboolean,
) -> jboolean {
    guard(JNI_FALSE, || {
        let (Some(d), Some(video)) = (unsafe { door(door_handle) }, unsafe { video(video_handle) })
        else {
            return JNI_FALSE;
        };
        let [Ok(width), Ok(height)] = [width, height].map(u32::try_from) else {
            return JNI_FALSE;
        };
        if width == 0 || height == 0 {
            return JNI_FALSE;
        }
        let Ok(screen) = cloche_rtc::screen_source(width, height) else {
            return JNI_FALSE;
        };
        let sound = (sound != JNI_FALSE).then(ShareSound::new);
        if let Ok(mut s) = video.screen.lock() {
            *s = Some(screen.clone());
        }
        if let Ok(mut s) = video.sound.lock() {
            s.clone_from(&sound);
        }
        jbool(d.share(Some(Screen {
            video: screen,
            sound,
        })))
    })
}

/// Stops sharing this member's screen; later frames and sound are dropped.
///
/// # Safety (Kotlin's side)
/// `door` and `video` are 0 or live handles from `doorNew` and `videoNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorShareStop(
    _env: JNIEnv,
    _class: JClass,
    door_handle: jlong,
    video_handle: jlong,
) {
    guard((), || {
        if let Some(video) = unsafe { video(video_handle) } {
            if let Ok(mut s) = video.screen.lock() {
                *s = None;
            }
            if let Ok(mut s) = video.sound.lock() {
                *s = None;
            }
        }
        if let Some(d) = unsafe { door(door_handle) } {
            d.share(None);
        }
    })
}

/// 10 ms of the share's sound: `ShareSound::FEED` 16-bit samples, left then
/// right, at 48 kHz. Ignored while not sharing sound, or for another length.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `videoNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_videoScreenSound(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    samples: JShortArray,
) {
    guard((), || {
        let Some(video) = (unsafe { video(handle) }) else {
            return;
        };
        let Some(sound) = video.sound.lock().ok().and_then(|s| s.clone()) else {
            return;
        };
        if env.get_array_length(&samples).ok() != i32::try_from(ShareSound::FEED).ok() {
            return;
        }
        let mut feed = [0i16; ShareSound::FEED];
        if env.get_short_array_region(&samples, 0, &mut feed).is_ok() {
            sound.feed(&feed);
        }
    })
}

/// One screen image (RGBA_8888, a direct buffer, rows `stride` bytes apart)
/// to send as this member's share. Ignored while not sharing, or when the
/// buffer is too short for the size.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `videoNew`; the buffer stays valid
/// (the image open) until this returns.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_videoScreenFrame(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    rgba: JByteBuffer,
    stride: jint,
    width: jint,
    height: jint,
    timestamp_us: jlong,
) {
    guard((), || {
        let Some(video) = (unsafe { video(handle) }) else {
            return;
        };
        let Some(screen) = video.screen.lock().ok().and_then(|s| s.clone()) else {
            return;
        };
        let [Ok(stride), Ok(width), Ok(height)] = [stride, width, height].map(u32::try_from) else {
            return;
        };
        let Ok(ptr) = env.get_direct_buffer_address(&rgba) else {
            return;
        };
        let Ok(len) = env.get_direct_buffer_capacity(&rgba) else {
            return;
        };
        if ptr.is_null() || !rgba_fits(len, stride as usize, width as usize, height as usize) {
            return;
        }
        let src = unsafe { std::slice::from_raw_parts(ptr, len) };
        // libyuv wants whole rows, the last one included: pad a buffer cut short.
        let whole = stride as usize * height as usize;
        let padded;
        let src = if src.len() >= whole {
            src
        } else {
            let mut v = vec![0u8; whole];
            v[..src.len()].copy_from_slice(src);
            padded = v;
            &padded[..]
        };
        let mut buffer = I420Buffer::new(width, height);
        let (sy, su, sv) = buffer.strides();
        let (dy, du, dv) = buffer.data_mut();
        // libyuv's "ABGR" is R, G, B, A in memory: Android's RGBA_8888.
        yuv_helper::abgr_to_i420(
            src,
            stride,
            dy,
            sy,
            du,
            su,
            dv,
            sv,
            width as i32,
            height as i32,
        );
        let mut frame = VideoFrame::new(VideoRotation::VideoRotation0, buffer);
        frame.timestamp_us = timestamp_us;
        screen.capture_frame(&frame);
    })
}

/// The members whose cameras are showing, each `"<id> <frames> <width> <height>"`.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `videoNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_videoTiles(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jobjectArray {
    let null = std::ptr::null_mut();
    let lines = guard(Vec::new(), || {
        let Some(video) = (unsafe { video(handle) }) else {
            return Vec::new();
        };
        let Ok(tiles) = video.tiles.lock() else {
            return Vec::new();
        };
        let mut lines: Vec<String> = tiles
            .iter()
            .filter(|(_, t)| t.at.elapsed() < TILE_GONE)
            .map(|(id, t)| format!("{id} {} {} {}", t.frames, t.size.0, t.size.1))
            .collect();
        lines.sort();
        lines
    });
    let Ok(array) = env.new_object_array(lines.len() as i32, "java/lang/String", JObject::null())
    else {
        return null;
    };
    for (i, line) in lines.iter().enumerate() {
        let Ok(s) = env.new_string(line) else {
            return null;
        };
        if env.set_object_array_element(&array, i as i32, s).is_err() {
            return null;
        }
    }
    JObjectArray::into_raw(array)
}

/// Draws `member`'s camera into `surface` from the next frame on, in place
/// of any surface it had. False if the surface has no native window.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `videoNew`; `surface` is a valid
/// `android.view.Surface`, and [videoHide] runs before it is destroyed.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_videoShow(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    member: JString,
    surface: JObject,
) -> jboolean {
    guard(JNI_FALSE, || {
        let (Some(video), Some(member)) = (unsafe { video(handle) }, string(&mut env, &member))
        else {
            return JNI_FALSE;
        };
        let raw = unsafe { ANativeWindow_fromSurface(env.get_raw(), surface.as_raw()) };
        if raw.is_null() {
            return JNI_FALSE;
        }
        let window = Window { raw, size: (0, 0) };
        let Ok(mut windows) = video.windows.lock() else {
            return JNI_FALSE;
        };
        windows.insert(member, window);
        jbool(true)
    })
}

/// Stops drawing `member`'s camera into `surface` and lets go of it. When this
/// returns, no frame is being drawn into it. A newer surface shown for the
/// same member stays: across an activity relaunch the old view's hide can
/// come after the new view's show.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `videoNew`; `surface` is the valid
/// `android.view.Surface` given to [videoShow].
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_videoHide(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    member: JString,
    surface: JObject,
) {
    guard((), || {
        let (Some(video), Some(member)) = (unsafe { video(handle) }, string(&mut env, &member))
        else {
            return;
        };
        // A Surface is one native window: the same pointer as at show.
        let raw = unsafe { ANativeWindow_fromSurface(env.get_raw(), surface.as_raw()) };
        if raw.is_null() {
            return;
        }
        if let Ok(mut windows) = video.windows.lock() {
            if windows.get(&member).is_some_and(|w| w.raw == raw) {
                windows.remove(&member);
            }
        };
        unsafe { ANativeWindow_release(raw) };
    })
}

/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `videoNew`, passed here once.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_videoFree(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    guard((), || {
        let ptr = handle as *const Video;
        if !ptr.is_null() {
            drop(unsafe { Arc::from_raw(ptr) });
        }
    })
}
